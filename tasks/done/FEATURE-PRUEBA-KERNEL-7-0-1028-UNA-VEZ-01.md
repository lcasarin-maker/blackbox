---
id: FEATURE-PRUEBA-KERNEL-7-0-1028-UNA-VEZ-01
kind: task
domain: KERNEL
title: "Probar una vez el kernel 7.0.0-1028 en el próximo reinicio, con regreso automático al 7.0.0-1025"
status: closed
severity: P2
origin: asserted
created: 2026-12-26
efecto: real
tipo_tarea: delicado
madurez: lista
depende_de: []
owns: ["tasks/backlog/FEATURE-PRUEBA-KERNEL-7-0-1028-UNA-VEZ-01.md", "tasks/evidence/FEATURE-PRUEBA-KERNEL-7-0-1028-UNA-VEZ-01/**"]
close_check: {"cmd": "grep -qE '^resultado=(ESTABLE|COLGO|XID|REGRESO) kernel=7\\.0\\.0-1028-nvidia horas=[0-9]+' tasks/evidence/FEATURE-PRUEBA-KERNEL-7-0-1028-UNA-VEZ-01/resumen.txt", "expect": "exit_zero", "ejercita": "real", "porque": "Falla hoy: no existe el resumen. Lo escribe la prueba supervisada tras arrancar el 1028."}
---

Voto de Luis, 2026-12-26: preparar los comandos para probar una vez el 1028, con el 1025 de respaldo. Los comandos los corre Luis.

Comprobado el 2026-12-26 con `modinfo`: el 1025 y el 1028 tienen el driver NVIDIA 580.196.07 firmado por Canonical; el 1028 tiene `r8127` e initrd. `saved_entry` es el 1025. No se ha arrancado el 1028.

## Antes de apagar

```
U=$(findmnt -no UUID /)
E="gnulinux-advanced-$U>gnulinux-7.0.0-1028-nvidia-advanced-$U"
sudo grep -c "gnulinux-7.0.0-1028-nvidia-advanced-$U" /boot/grub/grub.cfg    # esperado: 1
sudo grub-reboot "$E"
grub-editenv /boot/grub/grubenv list | grep -E '^(saved|next)_entry'         # saved = 1025, next = 1028
```

Si el conteo no es 1, no seguir: GRUB no valida el nombre. Para arrepentirse: `sudo grub-editenv /boot/grub/grubenv unset next_entry`.

Después, `sudo poweroff` y encender con el botón: el reinicio en caliente dio Xid 119 en la prueba del 1025.

## Después de encender

```
uname -r                                                      # 7.0.0-1028-nvidia
nvidia-smi --query-gpu=driver_version --format=csv,noheader   # 580.196.07
nmcli device status                                           # enP7s7 con cable-casa
```

Regreso: cualquier reinicio normal vuelve al 1025, porque `grub-reboot` vale para un solo arranque. Ante Xid, Oops o cuelgue, reiniciar y anotar el resultado.
