---
id: DEBT-APT-GUARDIA-KERNEL-EN-USO-01
kind: task
domain: GPU
title: "La guarda APT protege el kernel 6.17.0-1032 y deja sin proteger el kernel en uso y su módulo NVIDIA"
status: open
etapa: "4"
severity: P2
origin: measured
satd_family: UNCLASSIFIED_DEBT
created: 2026-12-25
efecto: codigo
close_check: {"cmd": "repo=adopted/system-config/usr_local_sbin_bb-apt-guardia; [ -e \"$repo\" ] || repo=adopted/pendiente-de-despliegue/usr_local_sbin_bb-apt-guardia; k=$(uname -r); hook=/usr/local/sbin/bb-apt-guardia; [ -x \"$hook\" ] && cmp -s \"$hook\" \"$repo\" && ! printf 'VERSION 3\\n\\nlinux-modules-nvidia-580-open-%s 1.0 arm64 same > - - none **REMOVE**\\n' \"$k\" | \"$hook\" 2>/dev/null && printf 'VERSION 3\\n\\ntree 1.0 arm64 same > - - none **REMOVE**\\n' | \"$hook\"", "expect": "exit_zero", "porque": "Falla hoy: /usr/local/sbin/bb-apt-guardia instalado sigue en la version estatica anterior (6.17.0-1032). Cierra cuando Luis instale el hook dinamico y aborte la remocion del modulo NVIDIA del kernel en uso dejando pasar un paquete inocuo."}
---

## Medido el 2026-12-25

- `uname -r`: `7.0.0-1025-nvidia`; `saved_entry` de GRUB apunta al mismo kernel.
- `data/apt-paquetes-criticos.txt` y el hook instalado (idéntico al del repo) nombran la imagen, los
  módulos y el módulo NVIDIA de `6.17.0-1032`. Ese módulo NVIDIA ya está quitado (`rc` en `dpkg -l`).
- `linux-image-7.0.0-1025-nvidia` está retenido (`hi`); `linux-modules-nvidia-580-open-7.0.0-1025-nvidia`
  no lo está (`ii`). `linux-modules-7.0.0-1025-nvidia` contiene además el driver de red `r8127`.

## Riesgo

Una transacción APT puede quitar el módulo NVIDIA o los módulos del kernel que arranca por defecto sin que
la guarda la aborte. El arranque siguiente quedaría sin GPU o sin red cableada.

## Arreglo

Proteger el kernel en uso y el de respaldo. Preferir que el hook los derive de `uname -r` y de `saved_entry`
a mantener una versión escrita a mano, que es lo que caducó. Si se deriva, actualizar el `close_check` antes
de ejecutar, con una prueba que ejercite el hook contra una transacción simulada.

Instalar exige `sudo` (`bb-root-run apt-guardia-instalar`) y permiso de Luis.
