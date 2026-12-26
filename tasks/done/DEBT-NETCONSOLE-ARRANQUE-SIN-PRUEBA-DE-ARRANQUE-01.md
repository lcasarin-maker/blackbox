---
id: DEBT-NETCONSOLE-ARRANQUE-SIN-PRUEBA-DE-ARRANQUE-01
kind: task
domain: SYSTEM
title: "netconsole-arranque entrego el kernel a la Dell en un arranque real"
status: done
closed_at: 2026-12-26
efecto: real
owns:
  - tasks/backlog/DEBT-NETCONSOLE-ARRANQUE-SIN-PRUEBA-DE-ARRANQUE-01.md
  - tasks/done/DEBT-NETCONSOLE-ARRANQUE-SIN-PRUEBA-DE-ARRANQUE-01.md
  - tasks/evidence/DEBT-NETCONSOLE-ARRANQUE-SIN-PRUEBA-DE-ARRANQUE-01/**
  - adopted/opt-in/LEEME.md
  - tools/opt_in_captura.sh
etapa: "4"
severity: P1
origin: split
split_from: DEBT-OBSERVADORES-CONSTRUIDOS-SIN-INSTALAR-01
created: 2026-11-16
close_check: {"ejercita": "real", "cmd": "grep -qE '^netcon_ext[0-9]+ .*\\(E' /proc/consoles && grep -q 'netconsole.netconsole=+' /proc/cmdline && ! test -d /sys/kernel/config/netconsole/bb && d=tasks/evidence/DEBT-NETCONSOLE-ARRANQUE-SIN-PRUEBA-DE-ARRANQUE-01 && grep -qE '^\\[ *([0-9]|1[0-9])\\.[0-9]+\\] .*netconsole: network logging started' $d/01-close-check.txt && grep -qE '^[0-9]+: .* 3,1287,9372225,-;' $d/03-dell-receipt.txt && grep -qE '^\\[ *9\\.372225\\] ' $d/03-dell-receipt.txt", "expect": "exit_zero", "porque": "Lee del kernel en marcha que la consola de red esta activa, viene de la linea de arranque y no de la capa runtime; y del recibo versionado, que netconsole inicio antes de los 19 s y que la Dell recibio una linea con la misma marca monotonica que el journal. Luis acepto el recibo el 2026-12-26 porque el journal vivo rota."}
---

## Que falta

Estado vigente: «Cierre (2026-12-26)», al final. Lo que sigue describe la situación del 2026-11-16.

Luis aplico `netconsole-arranque` el 2026-11-16 retirando antes el runtime. Efecto: hasta el proximo reinicio no hay netconsole
(la Dell no recibe el kernel). Riesgos declarados en `adopted/opt-in/LEEME.md` sin verificar: `r8127` y netpoll desde el initramfs
(un netpoll roto puede colgar un printk); el initramfs puede cargar netconsole antes de que udev renombre `enP7s7` y el destino
no nacer (`netconsole: <if> doesn't exist`).

## Prueba

Tras el primer reinicio en 6.17.0-1032: (1) el close_check de arriba; (2) la Dell recibe lineas del arranque (`netconsole-atom.log`);
(3) `journalctl -k -b | grep -i netconsole` sin `doesn't exist`. Si falla: `sudo bash tools/opt_in_captura.sh retrocede netconsole-arranque`
y reaplicar `netconsole-runtime`. Salida de emergencia: `adopted/opt-in/LEEME.md` (las entradas recovery de GRUB no llevan la capa).

## Voto de Luis 2026-11-26 (/vote): ejecutar al cerrar la sesión actual de Orca

- **Decidido:** dejar los comandos listos para ejecutarlos al cerrar la sesión de Orca.
- **Motivo:** evitar matar la sesión actual de `orca-ide` mientras se trabaja; se ejecuta en el próximo cierre/reinicio.
- **Descartado:** posponer sin fecha conservando el uptime actual sin probar `netconsole`, `watchdog` ni `bb reloj --ab 3`.

## Resultado 2026-12-25 (arranque en curso, iniciado 2026-12-15 22:49)

El arranque comprobado corre `7.0.0-1025-nvidia`, no el 6.17.0-1032 que cita «Prueba».
Recibos en `tasks/evidence/DEBT-NETCONSOLE-ARRANQUE-SIN-PRUEBA-DE-ARRANQUE-01/`.

1. close_check literal: `rc=0`; la línea es `[    7.892541] ... netconsole: network logging started`.
2. `journalctl -k -b | grep -i netconsole`: cero líneas con `doesn't exist`.
3. La Dell recibió líneas en formato netconsole de este arranque en `netconsole-atom.log` (líneas 673799, 673802 y 673805),
   con la misma marca monotónica que el journal local (9.372225 s, 9.372905 s, 9.386879 s).

Observaciones:

- El MAC local `ff:ff:...` del registro no impide la entrega, porque la Dell recibió las líneas; el destino configurado es
  unicast. No se registra como defecto. Inferencia sin comprobar en el fuente: al ligar por nombre de interfaz, ese campo no se usa.
- Cobertura menor que «el arranque entero»: netconsole arranca a 7.89 s tras `timeout waiting for carrier` y el enlace sube a
  8.25 s; la primera línea cruda localizada en la Dell es de 9.37 s. No se ha demostrado entrega de nada anterior al enlace.
  El texto de `adopted/opt-in/LEEME.md` y de `tools/opt_in_captura.sh` que prometía el arranque entero quedó corregido.
- La Dell recibe además en el mismo puerto las líneas con formato syslog; `journal-udp-forward.service` está activo y se
  describe como reenvío del journal a la Dell. No cuentan para el criterio 3.

## Por qué cambió la fuente (2026-12-26)

El close_check dio `rc=0` el 2026-12-25 (recibo 01) y da `rc=1` el 2026-12-26 en el mismo arranque: el journal ya no conserva
las líneas anteriores al 2026-12-16 15:00:41 y la de netconsole es del 2026-12-15 22:49. El arranque sí quedó probado; lo que
caduca es la fuente del comando.

## Cierre (2026-12-26)

Luis aceptó como fuente el recibo del arranque guardado en `tasks/evidence/`, porque el journal vivo rota. El close_check nuevo
exige además, en el kernel en marcha, la consola `netcon_ext` activa, el parámetro en la línea de arranque y ausencia de la capa
runtime. Límite: la recepción en la Dell se probó una vez, en el arranque del 2026-12-15; el comando no la repite.
