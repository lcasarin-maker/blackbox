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
close_check: {"cmd": "test -s ~/data/blackbox/pantalla-negra/arranques.txt && grep -E ' monitor=apagado_al_encender simpledrm=[^ ]+ resultado=ESCRITORIO_OK espera=lista xorg=presente captura=' ~/data/blackbox/pantalla-negra/arranques.txt", "expect": "exit_zero", "porque": "Exige un renglón del mismo arranque en frío con el monitor apagado al encender, escritorio visible, nodo DRM listo y log de Xorg presente."}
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

## Ronda 3: sacar el instalador de `enable-privileged.sh` (voto de Luis, 2026-12-11)

El push de `788a1d7c` lo rechaza la compuerta `clock-gpu-ab-required` de Temis. La fila se activa con cualquier cambio a `enable-privileged.sh` y exige evidencia de la prueba física A/B del tope de reloj, que no existe (`verify()` devuelve `status: unknown`, `could_not_run: 1`). La fila `watchdog-runtime-required` también falla, pero es consultiva (DECISIONS.md, 2026-12-01) y no bloquea.

Luis eligió mover la instalación y retirada del drop-in de GDM a un script propio y dejar `enable-privileged.sh` idéntico a `origin/master` (`53c006f9`). Descartados: `git push --no-verify` una vez (sienta precedente y el siguiente cambio a `enable-privileged.sh` choca igual), correr ahora la prueba A/B del reloj (horas con la GPU ocupada, choca con la prueba del kernel 1027) y dejar el commit sólo en local.

Criterio de la ronda:
- `git diff --quiet 53c006f9 HEAD -- enable-privileged.sh`.
- El script nuevo instala y retira con la misma salida y los mismos archivos que hoy, incluido el mensaje `GDM NVIDIA DRM wait installed. It takes effect on the next GDM start.`
- Las pruebas de `tests/test_config_entregable.py` apuntan al script nuevo y siguen fallando si se revierte cada corrección de la ronda 2.
- La ficha actualiza los comandos de despliegue y retirada.
- Lo ya instalado en el host no cambia.
- `git push --dry-run` no lo ejecuta el ejecutor. El integrador comprueba que la compuerta no selecciona `clock-gpu-ab-required`.

## Límites

- No tocar el kernel ni el driver: eso es de `FEATURE-PRUEBA-KERNEL-7-0-1027-UNA-VEZ-01`.
- Si la espera no basta, reportar el log y no encadenar más cambios sin nueva evidencia.

## Reproducción y despliegue

Ejecutar los comandos desde el checkout de Blackbox que contiene la corrección. En cada ensayo,
apagar por completo la Spark, encenderla con el monitor apagado y luego encender el monitor para
observar si llega al escritorio. Capturar cada ensayo en ese mismo arranque antes de reiniciar
GDM, cerrar sesión o apagar la Spark. Si la pantalla queda negra, hacer la captura por SSH como
el usuario del escritorio. Tomar primero una captura de referencia con la configuración actual.

```sh
bash tools/capture-gdm-boot.sh apagado_al_encender PANTALLA_NEGRA
```

Si el escritorio aparece, usar `ESCRITORIO_OK` como segundo argumento. El script pide `sudo`
para leer los registros del sistema y de GDM. Imprime `Capture directory:` y un renglón con el ID
de arranque, kernel, monitor, `simpledrm`, resultado, espera, presencia de Xorg y directorio de
captura. Copia los logs de Xorg cuyo último cambio ocurrió desde el arranque y guarda los journals
de kernel, GDM y Xorg con tiempo monotónico. Si sólo hay journals, conserva la captura, marca
`xorg=ausente` y sale con código 1. Una segunda captura del mismo arranque conserva ambos
directorios y sustituye su renglón en `arranques.txt`.

Luis aplica la espera con estos comandos, que preparan el siguiente arranque de GDM.

```sh
sudo ./enable-privileged.sh --gdm-nvidia-drm-only
systemctl show gdm.service -p DropInPaths -p ExecStartPre
```

La instalación imprime `GDM NVIDIA DRM wait installed. It takes effect on the next GDM start.`.
`systemctl show` debe listar `/etc/systemd/system/gdm.service.d/90-blackbox-nvidia-drm.conf`
en `DropInPaths` y `/usr/local/bin/bb-wait-nvidia-drm.sh` en `ExecStartPre`. La espera busca un
nodo DRM del controlador `nvidia`, cualquiera que sea su número, y registra `DRM_WAIT_READY`.
Si pasan unos 15 segundos sin encontrarlo, registra `DRM_WAIT_TIMEOUT` y deja que GDM intente
arrancar. El prefijo `-` en `ExecStartPre` permite que GDM también arranque si el ejecutable
de espera falta o falla.

Repetir el arranque en frío con el monitor apagado al encender y capturar el resultado observado.
Este comando busca un único arranque que cumpla las cuatro condiciones.

```sh
grep -E ' monitor=apagado_al_encender simpledrm=[^ ]+ resultado=ESCRITORIO_OK espera=lista xorg=presente captura=' \
  "$HOME/data/blackbox/pantalla-negra/arranques.txt"
```

Abrir el directorio indicado por `captura=` y comprobar que `DRM_WAIT_READY` precede al inicio
del Xorg que produjo el log. Comparar el tiempo monotónico de `gdm.journal` con el de Xorg. Si
persiste la pantalla negra, reportar el directorio de captura para revisar la causa.

Para retirar la corrección, Luis ejecuta lo siguiente.

```sh
sudo ./enable-privileged.sh --gdm-nvidia-drm-only --revert
systemctl show gdm.service -p DropInPaths -p ExecStartPre
```

La retirada imprime `GDM NVIDIA DRM wait removed.`. En `systemctl show` quedan los comandos y
drop-ins de GDM ajenos a la espera.
