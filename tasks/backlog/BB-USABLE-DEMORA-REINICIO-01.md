---
id: BB-USABLE-DEMORA-REINICIO-01
kind: task
title: "Reiniciar en cuanto bb-usable confirma el colapso, sin esperar otros seis minutos"
status: open
etapa: "4"
severity: P1
origin: measured
created: 2026-12-26
efecto: real
close_check: {"cmd": "python3 -m pytest -q tests/test_bb_usable_reboot_delay.py", "expect": "exit_zero", "ejercita": "real", "porque": "Hoy falla porque la prueba no existe. Debe levantar una unidad de usuario transitoria con el mismo WatchdogSec y una FailureAction inocua, alimentar al vigilante real con presion sintetica y medir el tiempo entre la confirmacion del colapso y el fallo de la unidad; debe fallar con el codigo actual."}
---

## Problema

`bin/bb-usable` confirma el colapso a los 300 s (`PSI_ACT_SOSTENIDO_S`) y entonces deja de acariciar el watchdog. systemd cobra 360 s (`WatchdogSec`) después de la última caricia. El reinicio llega a los 10–11 minutos; el propio comentario del archivo declara «~11 min en el peor caso». Es lectura del código, no una medición.

`WatchdogSec` no puede bajar sin más: cubre `PROBE_DEADLINE=300`, el plazo de una sonda que sigue viva. Son dos esperas distintas que hoy comparten un solo número.

## Origen

Lectura del código de `@svendowideit/gb10-stability` 2026.12.15.1 (MIT), que corrigió la misma suma de dos ventanas. Su autor informa que en su GB10 el OOM killer actuó entre 240 y 311 s; es dato suyo, sin reproducir aquí.

## Propuesta

Al confirmar el colapso, y sólo cuando la decisión sea «retiene», enviar `WATCHDOG=trigger` por `sd_notify`. Conserva `WatchdogSec=360` para la sonda colgada.

Decidir en la revisión, con las excursiones sanas ya medidas: hoy una recuperación (`BAJAS_PARA_CORTAR=2`) durante esos seis minutos cancela el reinicio; con el disparo inmediato esa salida desaparece.

No copiar de la extensión: una sola muestra baja reduce a la mitad su acumulador y cancela un reinicio ya decidido.

## Límites

Guarda que reinicia el equipo: cambio delicado, con suite completa y revisión independiente. Instalarlo o reiniciar `bb-usable.service` requiere permiso de Luis.
