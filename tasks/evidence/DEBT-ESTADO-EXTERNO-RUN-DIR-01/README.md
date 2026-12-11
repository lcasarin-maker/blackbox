# DEBT-ESTADO-EXTERNO-RUN-DIR-01

Ramas `lcasarin-maker/debt-estado-externo-run-dir-01`: blackbox `ed87fe84`, Delfos `a954afd5`. Pendientes de integrar.

## Origen de /run/bb-estado-externo
No encontré `tmpfiles.d`, unidad de sistema ni instalador que lo cree. El journal retenido empieza el 2026-12-08T18:52 y su primer evento de la unidad ya es el `PermissionError`. Inferencia: paso manual; sin demostrar.

## Lectores
Delfos `tools/bb_consulta.py`, Delfos `plugins/argo/src/panel/lectores.ts`, blackbox `tools/espacio_libre.py`.

## close_check
Base (antes del cambio):

    Job for bb-estado-externo.service failed because the control process exited with error code.
    rc=1
    Result=exit-code
    ExecMainStatus=1

Con la unidad nueva instalada:

    inactive
    rc=0
    Result=success
    ExecMainStatus=0
    {"estado": "OK", "vigente": true, "destino": "/run/user/1000/bb-estado-externo/estado_externo.json"}

Disparos del timer: Finished a las 21:02:54 y 21:03:24; el archivo persiste entre disparos.

Instalada frente a versionada: `cmp` service rc=0, timer rc=0.

## Pruebas rojo → verde
- blackbox base: `1 failed, 2 passed` (`test_estado_externo.py`); después: `9 passed` (con `test_espacio_libre.py`), `ruff`: `All checks passed!`
- Delfos base: `1 failed, 7 passed` (`test_bb_consulta.py`); después: `8 passed`, `ruff`: `All checks passed!`
- Argo: `orca plugin test .` `# pass 30 # fail 0`, rc=0; `orca plugin check . --json` rc=0. Sin rojo previo en base: el control negativo cubre la ruta.
- Sin ejecutar: suites completas.

## Controles negativos
    atenea_control_negativo verdict=PASS rc_prueba=1 archivo=systemd/bb-estado-externo.service sha256_mutado=3f699d2d0360b3f78f64622f36faaa7f2e634a1c5fc0475cf40914dcaaa4d286
    atenea_control_negativo verdict=PASS rc_prueba=1 archivo=tools/estado_externo.py sha256_mutado=f7cc1bac00f4e930c441480720aa30cea018e0509d34ceb443dfca24c8dd8153
    atenea_control_negativo verdict=PASS rc_prueba=1 archivo=tools/bb_consulta.py sha256_mutado=2af6dd09aaf2cd99adb140dc4623cf2037ef38668df1af15a698322540855463
    atenea_control_negativo verdict=PASS rc_prueba=1 archivo=plugins/argo/src/panel/lectores.ts sha256_mutado=396138db9fed7a8eeb7cf5bc4c74d34df2571994a8da6db7d8979674b9f2860a

## Hallazgos fuera de alcance
- `bb_consulta.estado_externo()` rechaza el archivo real: `sin sello `ts` numérico` (el productor publica `ts` ISO). Anotado en Delfos `tasks/residuales/delfos.md`.
- `espacio_libre.leer_disco_externo` responde `bloque disco ausente o ok=false`: `bb_testigo.py` publica `"disco": {"ok": False, "volumenes": []}` fijo.
