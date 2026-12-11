# Verificación de la espera de GDM

## Arranque físico pendiente

```sh
test -s ~/data/blackbox/pantalla-negra/arranques.txt && grep -q 'resultado=ESCRITORIO_OK' ~/data/blackbox/pantalla-negra/arranques.txt && grep -q 'monitor=apagado_al_encender' ~/data/blackbox/pantalla-negra/arranques.txt
```

Código de salida 1, sin salida, en la base `08785bc` y con el candidato. El registro de
arranques físicos sigue ausente. La ficha contiene el procedimiento para obtenerlo y
corroborar todos los campos de cierre en un mismo arranque.

## Comprobaciones locales

```console
$ bash adopted/system-config/usr_local_bin_bb-wait-nvidia-drm.sh
DRM_WAIT_READY /dev/dri/card1
$ ./enable-privileged.sh --gdm-nvidia-drm-only --dry-run
  [dry-run] install -D -m 0755 adopted/system-config/usr_local_bin_bb-wait-nvidia-drm.sh /usr/local/bin/bb-wait-nvidia-drm.sh
  [dry-run] install -D -m 0644 adopted/system-config/etc_systemd_system_gdm.service.d_90-blackbox-nvidia-drm.conf /etc/systemd/system/gdm.service.d/90-blackbox-nvidia-drm.conf
  [dry-run] systemctl daemon-reload
GDM NVIDIA DRM wait installed. It takes effect on the next GDM start.
$ ./enable-privileged.sh --gdm-nvidia-drm-only --revert --dry-run
  [dry-run] rm -f -- /etc/systemd/system/gdm.service.d/90-blackbox-nvidia-drm.conf
  [dry-run] systemctl daemon-reload
  [dry-run] rm -f -- /usr/local/bin/bb-wait-nvidia-drm.sh
GDM NVIDIA DRM wait removed.
$ PYTHONDONTWRITEBYTECODE=1 python3 -m pytest -q -p no:cacheprovider --basetemp="$HOME/scratch/blackbox/2026-12-10-gdm-wait/pytest" tests/test_config_entregable.py
..........                                                               [100%]
10 passed in 0.18s
$ ./tools/config_entregable.sh
adoptados: 50   sin camino a la maquina ni declaracion: 0
OK: cada adoptado se instala o esta declarado solo-registro.
$ shellcheck enable-privileged.sh adopted/system-config/usr_local_bin_bb-wait-nvidia-drm.sh tools/capture-gdm-boot.sh
$ ruff check tests/test_config_entregable.py
All checks passed!
$ python3 tools/inventario.py --check
[inventario] HALLAZGOS: 0
[inventario] OK: los dos inventarios describen el repo y la maquina.
```

Los comandos anteriores devolvieron 0. `systemd-analyze verify` sobre una copia de la
unidad GDM y el drop-in, que apunta a una copia ejecutable del script, devolvió 0.

## Simulación y controles negativos

`verify_wait.py` y `verify_capture.py`, en `~/scratch/blackbox/2026-12-10-gdm-wait/`,
ejercitaron copias con rutas aisladas. La espera encontró `card1` con `simpledrm` y `card0`
cuando NVIDIA ocupó ese número. Tanto `simpledrm` solo como NVIDIA sin nodo produjeron
`DRM_WAIT_TIMEOUT NVIDIA DRM device did not appear within 15 seconds; continuing GDM startup.`
La captura simulada copió Xorg de tres orígenes, excluyó un `.old` anterior al arranque,
sustituyó la fila al recapturar y conservó los journals con código 1 cuando faltó Xorg.

```sh
scratch="$HOME/scratch/blackbox/2026-12-10-gdm-wait"
tool="$HOME/projects/delfos/tools/atenea_control_negativo.py"
python3 "$tool" "$scratch/candidate" --guarda 'adopted/system-config/usr_local_bin_bb-wait-nvidia-drm.sh:[[ "$driver" == */nvidia ]]' --reemplazo 'true' --prueba "python3 '$scratch/verify_wait.py'" --log "$scratch/negative-driver.log"
python3 "$tool" "$scratch/candidate" --guarda 'adopted/system-config/usr_local_bin_bb-wait-nvidia-drm.sh:[[ -c "$node" ]]' --reemplazo 'true' --prueba "python3 '$scratch/verify_wait.py'" --log "$scratch/negative-node.log"
```

```text
atenea_control_negativo verdict=PASS rc_prueba=1 archivo=adopted/system-config/usr_local_bin_bb-wait-nvidia-drm.sh sha256_mutado=ae2c6b2a7b4e624e68ac39d1d62e36496f93023e2cf22f00ba2e424f997a8b4e log=~/scratch/blackbox/2026-12-10-gdm-wait/negative-driver.log
atenea_control_negativo verdict=PASS rc_prueba=1 archivo=adopted/system-config/usr_local_bin_bb-wait-nvidia-drm.sh sha256_mutado=73dfdc4a50f83675cbab7efead3ab88a4dca03398b610c91296342921bbc89a5 log=~/scratch/blackbox/2026-12-10-gdm-wait/negative-node.log
```

## Suite general de Blackbox

```sh
PYTHONDONTWRITEBYTECODE=1 python3 "$HOME/projects/delfos/tools/heavy_job.py" python3 -m pytest -q -p no:cacheprovider --basetemp="$HOME/scratch/blackbox/2026-12-10-gdm-wait/full-pytest"
```

```text
FAILED tests/test_bb_bash.py::test_control_negativo_smi_dice_TIMEOUT_cuando_el_driver_se_cuelga
FAILED tests/test_debt_registration_controls.py::test_debt_skip_test_demonio_al_dia_52
FAILED tests/test_dmem_modulo_llave.py::test_la_unidad_de_la_guardia_pasa_systemd_analyze_verify
3 failed, 4869 passed, 10 skipped, 3 deselected in 672.01s (0:11:12)
```

Código de salida 1. La ejecución empezó antes de alinear el nombre del ejecutable instalado.
Tras ese ajuste se repitieron la validación del drop-in, la simulación de instalación y retirada,
el inventario y las 10 pruebas del instalador.

La ejecución aislada en la base `08785bc6` reprodujo dos fallos. La prueba del daemon marcó
cuatro casos `COULD_NOT_RUN` por falta de acceso a `bb-usable.service`. La prueba de la unidad
DMEM recibió un aviso de systemd sobre una unidad del host. La prueba de `nvidia-smi` con
`KeyError: 'smi'` en la suite general pasó en una ejecución aislada tanto en la base como en
el candidato.

```sh
# Run from the isolated checkout at 08785bc6.
PYTHONDONTWRITEBYTECODE=1 python3 -m pytest -q -p no:cacheprovider --basetemp="$HOME/scratch/blackbox/2026-12-10-gdm-wait/pytest-base" tests/test_bb_bash.py::test_control_negativo_smi_dice_TIMEOUT_cuando_el_driver_se_cuelga tests/test_debt_registration_controls.py::test_debt_skip_test_demonio_al_dia_52 tests/test_dmem_modulo_llave.py::test_la_unidad_de_la_guardia_pasa_systemd_analyze_verify
# Run from the GDM worktree.
PYTHONDONTWRITEBYTECODE=1 python3 -m pytest -q -p no:cacheprovider --basetemp="$HOME/scratch/blackbox/2026-12-10-gdm-wait/pytest-smi" tests/test_bb_bash.py::test_control_negativo_smi_dice_TIMEOUT_cuando_el_driver_se_cuelga
```

```text
2 failed, 1 passed in 5.18s
1 passed in 3.90s
```

## Correcciones tras la revisión

```console
$ PYTHONDONTWRITEBYTECODE=1 python3 -m pytest -q -p no:cacheprovider --basetemp="$HOME/scratch/blackbox/2026-12-11-gdm-review/pytest-red" tests/test_config_entregable.py -k 'test_gdm_'
4 failed, 1 passed, 10 deselected in 0.14s
$ PYTHONDONTWRITEBYTECODE=1 python3 -m pytest -q -p no:cacheprovider --basetemp="$HOME/scratch/blackbox/2026-12-11-gdm-review/pytest-green" tests/test_config_entregable.py
15 passed in 0.22s
```

En rojo, la unidad transitoria del gestor de usuario devolvió 1 y dejó vacía su salida cuando
faltó el ejecutable de espera. El criterio anterior devolvió 0 con Xorg ausente, espera agotada
o coincidencias repartidas entre dos arranques. En verde, la unidad imprimió `MAIN_RAN` y el
criterio rechazó los tres registros incompletos. La prueba de cierre también aceptó un renglón completo.

```sh
scratch="$HOME/scratch/blackbox/2026-12-11-gdm-review"
candidate="$scratch/candidate"
drop_in=adopted/system-config/etc_systemd_system_gdm.service.d_90-blackbox-nvidia-drm.conf
ficha=tasks/backlog/DEBT-PANTALLA-NEGRA-ARRANQUE-01.md
test_file=tests/test_config_entregable.py
tool="$HOME/projects/delfos/tools/atenea_control_negativo.py"
python3 "$tool" "$candidate" --guarda "$drop_in:ExecStartPre=-" --reemplazo 'ExecStartPre=' --prueba "python3 -m pytest -q -p no:cacheprovider $test_file::test_gdm_main_command_runs_when_drm_wait_script_is_missing" --log "$scratch/negative-h1.log"
strict="grep -E ' monitor=apagado_al_encender simpledrm=[^ ]+ resultado=ESCRITORIO_OK espera=lista xorg=presente captura=' ~/data/blackbox/pantalla-negra/arranques.txt"
loose="grep -q 'resultado=ESCRITORIO_OK' ~/data/blackbox/pantalla-negra/arranques.txt && grep -q 'monitor=apagado_al_encender' ~/data/blackbox/pantalla-negra/arranques.txt"
python3 "$tool" "$candidate" --guarda "$ficha:$strict" --reemplazo "$loose" --prueba "python3 -m pytest -q -p no:cacheprovider $test_file::test_gdm_close_check_requires_one_complete_boot" --log "$scratch/negative-h2.log"
```

```text
atenea_control_negativo verdict=PASS rc_prueba=1 archivo=adopted/system-config/etc_systemd_system_gdm.service.d_90-blackbox-nvidia-drm.conf sha256_mutado=d6dc470470e340218a87cabdae1f54163548aa06d79f9cc2b79fd2744e3dd67c log=~/scratch/blackbox/2026-12-11-gdm-review/negative-h1.log
atenea_control_negativo verdict=PASS rc_prueba=1 archivo=tasks/backlog/DEBT-PANTALLA-NEGRA-ARRANQUE-01.md sha256_mutado=3bc55920c5685c1caae14415a18d3a991efa198612aa471bdb84a87d66de77c0 log=~/scratch/blackbox/2026-12-11-gdm-review/negative-h2.log
```

El `close_check` actualizado devolvió `close_check rc=1` contra el registro real. El arranque en
frío sigue pendiente.
