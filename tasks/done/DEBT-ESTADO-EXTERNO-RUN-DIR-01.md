---
id: DEBT-ESTADO-EXTERNO-RUN-DIR-01
kind: debt
domain: servicios
title: "bb-estado-externo falla desde el 2026-12-08: /run/bb-estado-externo no existe tras reiniciar"
status: closed
severity: P2
origin: detected
created: 2026-12-10
close_check: {"cmd": "bash -c 'set -e; systemctl --user start bb-estado-externo.service; systemctl --user is-failed bb-estado-externo.service && exit 1; test \"$(systemctl --user show bb-estado-externo -p ExecMainStatus --value)\" = 0'", "expect": "exit_zero", "porque": "Desde 2026-12-08T18:53 la unidad termina con PermissionError: [Errno 13] Permission denied: '/run/bb-estado-externo' en tools/estado_externo.py:227 (destino.parent.mkdir). Una unidad de usuario no puede crear directorios en /run; tras el reinicio el directorio ya no existe (medido 2026-12-10)."}
---

## Origen

Luis votó el 2026-12-10 arreglar este servicio caído.

`~/.config/systemd/user/bb-estado-externo.service` ejecuta:

`python3 -m tools.estado_externo --traer ~/.local/share/blackbox/externo/testigo.json --destino /run/bb-estado-externo/estado_externo.json`

Falla cada vez que se dispara, con `status=1` y `PermissionError` al crear `/run/bb-estado-externo`.

## Encargo

1. Averigua cómo existía antes `/run/bb-estado-externo`: un `tmpfiles.d`, un paso manual o una unidad de sistema. Averigua también quién lee `estado_externo.json` en esa ruta (`rg -n "bb-estado-externo|estado_externo.json"` en blackbox, Delfos y las unidades de `~/.config/systemd/user/`).
2. Corrige con la vía que no requiera privilegios. Por ejemplo, `RuntimeDirectory=bb-estado-externo` en la unidad de usuario y destino `%t/bb-estado-externo/estado_externo.json`. Actualiza en el mismo cambio a todos los lectores.
3. Si la unidad no está versionada en el repo, versiónala donde blackbox guarda sus unidades, o documenta el procedimiento de instalación.
4. Prueba rojo→verde del destino en un directorio de ejecución inexistente, más una ejecución real del servicio con `ExecMainStatus=0`.

No uses `sudo`. Si la única vía requiere privilegios, detente y repórtalo con el comando exacto.

## OWNS

- `tools/estado_externo.py` y sus pruebas
- `~/.config/systemd/user/bb-estado-externo.service` y `bb-estado-externo.timer`
- lectores de `estado_externo.json` identificados en el paso 1
- `tasks/evidence/DEBT-ESTADO-EXTERNO-RUN-DIR-01/`

## Cierre (2026-12-11)

Integrada en `main` con el merge `04cb32c5`. El close_check corrió tras integrar: la unidad quedó `inactive`, no `failed`, con `ExecMainStatus=0`, y el archivo existe en `/run/user/1000/bb-estado-externo/estado_externo.json`. La evidencia del ejecutor está en `tasks/evidence/DEBT-ESTADO-EXTERNO-RUN-DIR-01/README.md`.

Residuales P2, anotados en Delfos `tasks/residuales/delfos.md`:
- `bb_consulta` rechaza el `ts` en formato ISO;
- `bb_testigo.py` publica un bloque de disco fijo.
