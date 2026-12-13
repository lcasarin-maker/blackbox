---
id: FEATURE-PRUEBA-KERNEL-7-0-1027-UNA-VEZ-01
kind: task
domain: GPU
title: "Probar una vez el kernel 7.0.0-1027 con driver 580.196.07, con respaldo del 580.178 y regreso al 6.17.0-1032"
status: open
etapa: "4"
severity: P2
origin: asserted
satd_family: UNCLASSIFIED_DEBT
created: 2026-12-10
close_check: {"cmd": "test -s ~/data/blackbox/prueba-kernel-1027/resumen.txt && grep -q 'resultado=' ~/data/blackbox/prueba-kernel-1027/resumen.txt", "expect": "exit_zero", "porque": "Falla hoy (no existe el resumen). Cierra cuando la prueba supervisada deja resumen.txt con resultado=ESTABLE|COLGO|XID|REGRESO y el kernel en el que quedó la ATOM."}
---

## Decisión de Luis, 2026-12-10 (boleta «Kernel 1027»)

Elegido: probar 1027 una vez, con camino de regreso. Descartado: esperar a que las notas de versión
de DGX Spark listen el 580.196 (era la opción recomendada; Luis pidió revisar a fondo y luego eligió
probar). Antecedente: `DECISIONS.md` 2026-11-09 (plan escalonado hacia 7.0) y la prueba del 1025
(`tasks/archive/FEATURE-PRUEBA-KERNEL-7-0-1025-UNA-VEZ-01.md`).

## Lo medido antes de decidir (2026-12-10)

- El Dashboard falló con `bb-apt-guardia: esta transaccion quita paquetes criticos de la plataforma:
  nvidia-driver-580-open`. La guarda abortó antes de dpkg: `dpkg --audit` y `apt-get check` limpios.
- Causa: `linux-modules-nvidia-580-open-6.17.0-1032-nvidia 6.17.0-1032.32+1` (en hold) exige
  `nvidia-kernel-common-580 (<= 580.178.04-1)`. No existe módulo 580.196 para 6.17. Con las
  retenciones, apt resuelve quitando el driver.
- `apt-get -s --ignore-hold install linux-nvidia-hwe-24.04 linux-modules-nvidia-580-open-nvidia-hwe-24.04
  nvidia-driver-580-open nvidia-kernel-common-580 nvidia-utils-580 nvidia-compute-utils-580`: la única
  remoción es `linux-modules-nvidia-580-open-6.17.0-1032-nvidia`; el 1025 recibe módulo `+1`
  compatible con 580.196 (queda como kernel de respaldo con GPU).
- Changelog de linux-nvidia-7.0 7.0.0-1027.28~24.04.1 (Launchpad, 2026-12-05): sólo parches de
  seguridad (LP #2178418, CVE-2026-99312) y stable (LP #2171596); nada sobre GB10, Xid ni freezes.
  Nadie en el foro reporta correr 1027. NVIDIA (zneill, hilo 387939, 2026-11-05) sigue investigando
  Xid/Oops/watchdog de 7.0.

## Secuencia (los comandos sudo los corre Luis)

1. Respaldo del driver actual: `dpkg-repack` de los 15 paquetes 580.178 + módulo 6.17 a
   `~/archive/rollback-nvidia-580.178/`.
2. Quitar holds del módulo 6.17 y de 1025, instalar con la guarda permitida una vez.
3. `grub-reboot` al 1027 (GRUB_DEFAULT sigue en 6.17) y **apagado en frío** (el reinicio en caliente
   dio Xid 119 en la prueba del 1025).
4. Observar con carga real; registrar `resumen.txt`.
5. Regreso: 1025 (ya con módulo 196) o 6.17 reinstalando los .deb del paso 1.

## Límites

- Si aparece Xid 13/154/119, Oops o corte duro: regreso inmediato y post en el hilo 387939.
- No mezclar con Ubuntu 26.04 ni con otras actualizaciones.

## Estado antes del apagado (2026-12-10)

- Paso 1 hecho: 15 .deb en `~/archive/rollback-nvidia-580.178` (dpkg-repack).
- Paso 2 hecho: driver 580.196.07, módulo 1027 7.0.0-1027.28~24.04.1, módulo 1025 `+1`; módulo 6.17 quitado.
- GRUB: `saved_entry` = 7.0.0-1025 (respaldo con GPU), `next_entry` = 7.0.0-1027. `bb_punto_entry` sigue en
  6.17 (arranca sin GPU; volver con los .deb del paso 1).
- No correr `apt autoremove` durante la prueba: quitaría el módulo 1025 y `nvidia-firmware-580-580.178.04`.
- Docker: `docker system prune -a` borró la imagen de nemotron; hay que volver a descargarla para la carga.

## Arranques tras el apagado (2026-12-10, journal)

- 23:33:41 1027, 1 min: pantalla negra según Luis; apagado ordenado (`poweroff.target`), sin Xid/Oops/pánico.
- 23:37:18 1025 (saved_entry), 3 min: pantalla negra; apagado ordenado, sin Xid/Oops.
- 23:40:47 1027, escritorio OK. `nvidia-smi` 580.196.07; `dmesg` sin Xid/NVRM/Oops/GSP.
- En los dos arranques negros gdm arrancó y abrió la sesión X (`gdm-x-session`), y NO aparece
  `simpledrm` (nvidia-drm toma minor 0). En el arranque bueno `simpledrm` se registra primero (minor 0)
  y nvidia-drm queda en minor 1. Hipótesis sin confirmar: el firmware no entregó framebuffer porque el
  monitor no respondió al encender; pasó también en 1025, así que no se atribuye al 1027.
- `nvidia-spark-initcall-bl` 1.0-2 instalado.
- `cable-casa` no se activó: netconsole levanta enP7s7 antes que NetworkManager y NM la asume como
  externa (perfil temporal `enP7s7`, sin IPv4).
