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
