---
id: DEBT-RED-CABLEADA-NETCONSOLE-NM-01
kind: task
domain: SYSTEM
title: "Red cableada sin IPv4 al arrancar: netconsole levanta enP7s7 antes que NetworkManager; el ajuste que lo corrige sólo vive en el host"
status: open
etapa: "4"
severity: P2
origin: asserted
satd_family: UNCLASSIFIED_DEBT
created: 2026-12-26
close_check: {"cmd": "cmp -s adopted/system-config/etc_NetworkManager_conf.d_90-enP7s7-no-assume.conf /etc/NetworkManager/conf.d/90-enP7s7-no-assume.conf && grep -qE '^[0-9]{4}-[0-9]{2}-[0-9]{2} [0-9][^ ]* netconsole=antes_de_nm perfil=cable-casa ipv4=si intervencion=no$' tasks/evidence/DEBT-RED-CABLEADA-NETCONSOLE-NM-01/arranques.txt", "expect": "exit_zero", "porque": "Exige que el ajuste del host sea el versionado y un arranque real en que netconsole levantó la interfaz antes que NetworkManager y el perfil obtuvo IPv4 sin intervención."}
---

## Evidencia

- 2026-12-10, arranque 23:40 (`FEATURE-PRUEBA-KERNEL-7-0-1027-UNA-VEZ-01`): `cable-casa` no se activó.
  netconsole levantó `enP7s7` antes que NetworkManager, que la asumió como externa (perfil temporal
  `enP7s7`, sin IPv4).
- El host tiene `/etc/NetworkManager/conf.d/90-enP7s7-no-assume.conf`, fechado 2026-12-10 23:43:06:

  ```ini
  [device-enP7s7]
  match-device=interface-name:enP7s7
  keep-configuration=no
  ```

- Medido 2026-12-26: ese archivo no aparece en el repo ni en su historial (`git log -S'no-assume' --all`
  sin resultados). Una reinstalación lo perdería.
- Arranque del 2026-12-15 22:48 (7.0.0-1025): `/var/log/dmesg` muestra la misma condición a los 3.87 s,
  `netpoll: netconsole: device enP7s7 not up yet, forcing it`. El 2026-12-26 `cable-casa` está activa en
  `enP7s7`. El enlace subió a los 8.25 s y a los 13.43 s el kernel ya recibía paquetes dirigidos a la IPv4 de `enP7s7`: había IPv4 activa, pero esto no acredita qué perfil la configuró. El journal de NetworkManager de ese arranque ya no está, así que no consta si se activó sola.

## Trabajo

1. **Hecho:** versionar el ajuste en `adopted/system-config/etc_NetworkManager_conf.d_90-enP7s7-no-assume.conf` y
   conectarlo a la vía habitual de instalación, comprobación de deriva y retirada. Luis aplica `sudo`.
2. En el próximo reinicio, antes de tocar la red, registrar en
   `tasks/evidence/DEBT-RED-CABLEADA-NETCONSOLE-NM-01/arranques.txt` un renglón con fecha, kernel,
   `netconsole=`, `perfil=`, `ipv4=` e `intervencion=`. No incluir direcciones ni nombre del equipo.

## Límites

- No retirar netconsole: es el registro remoto de las caídas.
- No reiniciar ni reactivar la conexión para fabricar el renglón.
