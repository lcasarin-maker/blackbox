---
id: FEATURE-PRUEBA-FBDEV0-ARRANQUE-HDMI-01
kind: task
domain: GPU
title: "Probar nvidia_drm fbdev=0 para que el arranque no toque el monitor HDMI y el GSP no se cuelgue"
status: open
severity: P2
origin: asserted
satd_family: UNCLASSIFIED_DEBT
created: 2026-12-28
depende_de: []
close_check: {"cmd": "grep -qE '^resultado=(FUNCIONA|FALLA) arranques=[0-9]+ xid119=[0-9]+' tasks/evidence/FEATURE-PRUEBA-FBDEV0-ARRANQUE-HDMI-01/resumen.txt", "expect": "exit_zero", "porque": "Falla hoy: no existe el resumen. Se escribe al terminar la prueba, funcione o no."}
---

Pedido de Luis, 2026-12-28: dejar la prueba registrada para hacerla después. Los comandos los corre Luis.
No se ha aplicado ningún cambio en la máquina.

## Antecedente

`DEBT-PANTALLA-NEGRA-ARRANQUE-01` y el comentario del 2026-12-28 en
https://github.com/NVIDIA/open-gpu-kernel-modules/issues/1682

- Con el HDMI conectado al encender, 5 de 8 arranques dieron `Unable to read EDID` y 4 de esos 5, Xid 119.
- También se cuelga sin GDM ni Xorg.
- Un arranque sin HDMI quedó sano. Al conectarlo unos 2 minutos después, el EDID se leyó bien.

## Hipótesis (sin probar)

El primer `Unable to read EDID` sale cuando nvidia-drm prepara la consola gráfica (`fb0`). Con `fbdev=0` esa
consola no se crea, así que el driver podría no consultar el monitor hasta que se le pida, minutos después.
Puede fallar: el driver o el GSP podrían consultar el conector de todas formas.

## Antes de empezar

- La prueba reinicia la ATOM y tumba vLLM. Guardar el trabajo.
- Confirmar que no corre un respaldo: `pgrep -af "rsync|respaldar|atom_respaldo"` sin resultados.
- La ATOM quedó en `multi-user.target` (arranca sin escritorio). Dejarla así: `systemctl get-default`.
- Kernel 7.0.0-1025. Confirmar `saved_entry` con `grub-editenv /boot/grub/grubenv list`.
- HDMI **conectado**: es la condición que falla.

## Prueba

1. En la ATOM:

```
echo "options nvidia_drm fbdev=0" | sudo tee /etc/modprobe.d/zz-bb-prueba-fbdev.conf && sudo update-initramfs -u -k 7.0.0-1025-nvidia && sudo poweroff
```

2. Quitar la corriente un minuto, encender y esperar 5 minutos sin cambiar la entrada del monitor.
3. Desde otra máquina, por SSH:

```
sudo bash -c 'S=/sys/class/drm/card0-HDMI-A-1; uptime; cat /sys/module/nvidia_drm/parameters/fbdev; timeout 30 nvidia-smi -L; echo detect > $S/status; sleep 8; cat $S/status; wc -c $S/edid; timeout 30 nvidia-smi -L; journalctl -k -b --no-pager | grep -iE "EDID|Xid"; echo FIN' 2>&1 | tee ~/projects/diag-video6.txt
```

Si `card0-HDMI-A-1` no existe, buscar el nombre con `ls /sys/class/drm`: con simpledrm presente, NVIDIA es `card1`.

4. Sano sólo si se cumple todo: `fbdev` en `N`, `nvidia-smi -L` responde las dos veces, HDMI `connected`, EDID
   mayor que 0, sin `Unable to read EDID` y sin Xid.
5. Si está sano, abrir el escritorio con `sudo systemctl start gdm3` y confirmar que hay imagen.

## Criterio

La falla es intermitente: un arranque bueno no prueba nada. Repetir hasta 3 arranques sanos seguidos.
Un solo Xid 119 cuenta como `FALLA`.

Registrar en `tasks/evidence/FEATURE-PRUEBA-FBDEV0-ARRANQUE-HDMI-01/resumen.txt` una línea final:

```
resultado=FUNCIONA arranques=3 xid119=0
```

- **FUNCIONA:** automatizar la espera, la detección y el inicio de GDM en una unidad de systemd, volver a probar 3
  arranques con ella y avisar en el issue #1682.
- **FALLA:** deshacer el cambio, reportarlo en el #1682 y probar USB-C a DisplayPort.

## Deshacer

```
sudo rm /etc/modprobe.d/zz-bb-prueba-fbdev.conf && sudo update-initramfs -u -k 7.0.0-1025-nvidia
```

Si queda colgada: `sudo poweroff`, desconectar el HDMI, encender, esperar 5 minutos, reconectar el HDMI e iniciar
GDM con `sudo systemctl start gdm3`.

Para volver a arrancar con escritorio: `sudo systemctl set-default graphical.target`.

## Límites

- No mezclar con cambios de kernel, driver o firmware: una sola variable a la vez.
- Con `fbdev=0` puede no haber consola de texto en pantalla antes del escritorio. Tener SSH disponible.
