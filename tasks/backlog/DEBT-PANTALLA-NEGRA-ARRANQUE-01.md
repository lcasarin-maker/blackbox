---
id: DEBT-PANTALLA-NEGRA-ARRANQUE-01
kind: task
domain: GPU
title: "Pantalla negra al arrancar: Xorg falla con «Failed to query PCI info» cuando no hay simpledrm; gdm debe esperar a nvidia-drm"
status: open
severity: P2
origin: asserted
satd_family: UNCLASSIFIED_DEBT
created: 2026-12-10
close_check: {"cmd": "test -s ~/data/blackbox/pantalla-negra/arranques.txt && grep -q 'resultado=ESCRITORIO_OK' ~/data/blackbox/pantalla-negra/arranques.txt && grep -q 'monitor=apagado_al_encender' ~/data/blackbox/pantalla-negra/arranques.txt", "expect": "exit_zero", "porque": "Falla hoy (no existe el registro). Cierra cuando un arranque en frío con el monitor apagado al encender llega al escritorio con la corrección desplegada, registrado con el log de Xorg de ese arranque."}
---

## Decisión de Luis, 2026-12-10

Ficha + hábito: mientras tanto se prende el monitor antes que la Spark. Descartado: sólo el hábito (no
cubre la carrera de gdm) y dejar la Spark sin escritorio local (pierde la pantalla física).

## Evidencia (2026-12-10, prueba del kernel 1027: `FEATURE-PRUEBA-KERNEL-7-0-1027-UNA-VEZ-01`)

- Tres arranques: 23:33 1027 negro, 23:37 1025 negro, 23:40 1027 escritorio OK. Sin Xid/Oops/pánico.
- Arranques negros: no aparece `simpledrm`; `nvidia-drm` toma `/dev/dri/card0`. Arranque bueno:
  `simpledrm` en minor 0 y `nvidia-drm` en minor 1; Xorg usa `/dev/dri/card1`.
- `~/.local/share/xorg/Xorg.0.log.old` (arranque 23:37, 1025, driver 580.196.07):
  `(EE) NVIDIA(GPU-0): Failed to get virtual display support info.` /
  `(EE) NVIDIA(GPU-0): Failed to query PCI info` / `(EE) no screens found`.
- Orden en 23:37: `gdm.service` arranca 23:37:22, `nvidia-drm` inicializa 23:37:23 (gdm antes que el
  driver). En 23:40 (bueno): nvidia-drm 23:40:52 y luego gdm. En 23:33 (negro) gdm arrancó 27 s después
  de nvidia-drm: la carrera no explica ese caso; su log de Xorg se sobrescribió.

## Trabajo

1. Conservar el log de Xorg de cada arranque (hoy sólo quedan `Xorg.0.log` y `.old`).
2. Reproducir: arranque en frío con el monitor apagado al encender; capturar log de Xorg y journal.
3. Corrección candidata: drop-in de `gdm.service` que espere a que `nvidia-drm` haya inicializado (por
   ejemplo, a que exista el nodo DRM del GPU NVIDIA) antes de arrancar. Versionarla en
   `adopted/system-config/` y desplegarla con la vía habitual (Luis aplica sudo).
4. Repetir el arranque en frío con monitor apagado y registrar en
   `~/data/blackbox/pantalla-negra/arranques.txt` una línea por arranque con `kernel=`, `monitor=`,
   `simpledrm=`, `resultado=`.

## Límites

- No tocar el kernel ni el driver: eso es de `FEATURE-PRUEBA-KERNEL-7-0-1027-UNA-VEZ-01`.
- Si la espera no basta, reportar el log y no encadenar más cambios sin nueva evidencia.
