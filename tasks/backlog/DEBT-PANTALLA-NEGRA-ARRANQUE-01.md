---
id: DEBT-PANTALLA-NEGRA-ARRANQUE-01
kind: task
domain: GPU
title: "Pantalla negra al arrancar: Xorg falla con «Failed to query PCI info» cuando no hay simpledrm; gdm debe esperar a nvidia-drm"
status: open
etapa: "4"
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

## Incidente 2026-12-27: HDMI desconectado con la espera de GDM ya instalada

La espera de GDM no evitó esta pantalla negra. Xorg sí arrancó y el conector HDMI del GPU quedó
`disconnected`. Es un síntoma distinto al de los arranques del 2026-12-10, donde Xorg fallaba.

| Arranque | Kernel | Condición | Resultado |
|---|---|---|---|
| 23:01 | 7.0.0-1028 | reinicio con el monitor prendido, según Luis | negra; `card0-HDMI-A-1` `disconnected` |
| 23:24 | 7.0.0-1025 | tras `sudo poweroff`; volvió a encender sin un corte de corriente completo | negra, según Luis; pero Xorg registró el monitor conectado y puso 5120x1440. Duró ~1 min |
| 23:31 | 7.0.0-1025 | tras desconectar de la corriente la ATOM y el monitor | escritorio visible; HDMI `connected` |

Medido en el arranque de las 23:01:

- `gdm.service` activo, `bb-wait-nvidia-drm.sh` con `status=0/SUCCESS`, Xorg y gnome-shell en `nvidia-smi`.
- Driver 580.196.07; `modeset=1` como única opción `modeset` en `modprobe.d`; NVIDIA en `card0`.
- Sin líneas `xid` ni `oops` en el journal del kernel.
- `echo detect` en el conector durante 80 s, con cambio de entrada del monitor: siempre `disconnected`.
- Luis probó los cables y descartó que fueran la causa.

Lo que resolvió: `sudo poweroff`, quitar la corriente a la ATOM y al monitor, prender primero el monitor
en HDMI 1 y después la ATOM. No se sabe cuál de los dos equipos estaba trabado, porque se cortó la
corriente a ambos a la vez. Tampoco se ha probado que sea la misma causa que la del 2026-12-10.

Captura del arranque de las 23:01:
`~/data/blackbox/pantalla-negra/3356450f-76dc-4133-bd82-2f16f8f7f3d2.46BIC6/` (journal completo en
`completo.journal`). No tiene renglón en `arranques.txt`: `capture-gdm-boot.sh` abortó con `Failed to
add match`, porque `journalctl --boot` exige el ID unido con `=` y sin guiones. El script quedó corregido
el mismo día en el árbol de trabajo, sin commit y sin volver a ejecutarlo en la ATOM.

Siguiente vez: cortar la corriente sólo a uno de los dos equipos, primero al monitor, para saber cuál se traba.

### Comparación de siete arranques: el EDID ilegible separa los malos (2026-12-27, 23:55)

Fuente: `~/projects/diag-video.txt` (journal filtrado, hasta 120 líneas por arranque). Monitor: Samsung
Odyssey G91F por HDMI. Driver 580.196.07 en todos. `modeset=Y` y `fbdev=Y` leídos en el de las 23:49.

| Arranque | Kernel | `Unable to read EDID` | simpledrm | Xorg ve el monitor | Xid 119 |
|---|---|---|---|---|---|
| 26-dic 12:21 | 1025 | no | sí | sí, 5120x1440 | no |
| 27-dic 23:00 | 1028 | sí | no | no | no |
| 27-dic 23:24 | 1025 | no | no | sí, 5120x1440 | no |
| 27-dic 23:31 | 1025 | no | sí | sí, 5120x1440 | no |
| 27-dic 23:37 | 1028 | sí | no | sin dato en el extracto | sí, a los 25.9 s |
| 27-dic 23:45 | 1025 | sí | no | no | sí, a los 31.3 s |
| 27-dic 23:49 | 1025 | sí | no | no | sí, a los 31.2 s |

- `nvidia-modeset: Unable to read EDID for display device Samsung Odyssey G91F (HDMI-0)` aparece en los
  cuatro arranques malos y en ninguno de los otros tres. Pasa con 1025 y con 1028: el kernel no los separa.
- En los tres Xid 119 el proceso es Xorg, y el EDID ilegible aparece antes (6 a 8 s).
- `modeset=0` no es necesario para la falla: ocurrió con `modeset=Y`. Eso contradice como causa suficiente
  lo anotado en el issue NVIDIA/open-gpu-kernel-modules#1682.
- Sin probar: que el EDID ilegible cause el Xid 119. Es una asociación en siete arranques.

### Pruebas sin escritorio y sin HDMI (2026-12-28, kernel 1025, `multi-user.target`)

| Arranque | HDMI al encender | EDID | Xid 119 | Resultado |
|---|---|---|---|---|
| 00:02 | conectado, tras cortar la corriente a la ATOM y al monitor | ilegible | sí, ~41 s; proceso `nvidia-smi`, GDM inactivo | sin video |
| ~00:12 | desconectado; conectado en caliente a las 00:14:44, unos 2 min después | leído, 256 bytes, sumas correctas | no | estática multicolor sin escritorio; escritorio visible al iniciar GDM |

- La GPU se cuelga también sin GDM ni Xorg: esperar para abrir el escritorio no evita la falla.
- Cortar la corriente a ambos equipos no la evita de forma fiable (falló en el de las 00:02).
- Un solo arranque sin HDMI: apunta a la conexión HDMI durante el arranque, no lo demuestra.
- Evidencia: `~/projects/diag-video2.txt` a `diag-video5.txt`; EDID en `~/projects/g91f-edid.bin` (contiene el
  número de serie del monitor: no publicarlo); `~/data/blackbox/pantalla-negra/nvidia-bug-report.log.gz`,
  tomado a las 23:57 con la GPU colgada.

Rodeo temporal: encender sin HDMI, esperar, conectar el HDMI, confirmar EDID mayor que 0 e iniciar GDM.
El equipo queda en `multi-user.target`; se revierte con `sudo systemctl set-default graphical.target`.

Prueba siguiente: `FEATURE-PRUEBA-FBDEV0-ARRANQUE-HDMI-01` (arrancar con `nvidia_drm fbdev=0`). Si falla, probar
una salida USB-C a DisplayPort. Publicado en el issue NVIDIA/open-gpu-kernel-modules#1682 el 2026-12-28.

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
sudo ./tools/install-gdm-nvidia-drm.sh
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
sudo ./tools/install-gdm-nvidia-drm.sh --revert
systemctl show gdm.service -p DropInPaths -p ExecStartPre
```

La retirada imprime `GDM NVIDIA DRM wait removed.`. En `systemctl show` quedan los comandos y
drop-ins de GDM ajenos a la espera.
