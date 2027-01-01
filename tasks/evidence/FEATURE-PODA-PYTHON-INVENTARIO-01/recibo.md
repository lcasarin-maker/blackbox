# Recibo, ronda 2

## Criterio de cierre sobre el commit `bd518856` (árbol limpio)

El commit que añade este recibo no cambia ningún instrumento ni dato. Script usado: los comandos que siguen, con `/usr/bin`
primero en `PATH`.

```text
$ git rev-parse --short HEAD; git status --porcelain | wc -l
bd518856
0
rc=0

$ <close_check de la ficha>: cd tasks/evidence/FEATURE-PODA-PYTHON-INVENTARIO-01 && test -s lista.txt && cmp <(sort lista.txt) <(cut -f1 veredictos.tsv | sort) && ! cut -f2 veredictos.tsv | grep -vxE 'RETIRAR|ABSORBER|CONSERVAR' && (set -o pipefail; bash genera_lista.sh | cmp - lista.txt)
rc=0

$ cd tasks/evidence/FEATURE-PODA-PYTHON-INVENTARIO-01 && set -o pipefail && bash genera_lista.sh | cmp - lista.txt
rc=0

$ cd tasks/evidence/FEATURE-PODA-PYTHON-INVENTARIO-01 && python3 comprueba_consumidores.py
filas=115 sin_evidencia=0 unidades_aparte=['systemd/bb-daily.service']
rc=0

$ set -o pipefail; bash tasks/evidence/FEATURE-PODA-PYTHON-INVENTARIO-01/simula_retiro.sh "$HOME/scratch/blackbox/poda-inventario"
base collect_rc=0: 4523/4526 tests collected (3 deselected)
base inventario_rc=0: [inventario] OK: los dos inventarios describen el repo y la maquina.
1-unidades-muertas collect_rc=0: 4523/4526 tests collected (3 deselected)
1-unidades-muertas inventario_rc=0: [inventario] OK: los dos inventarios describen el repo y la maquina.
2-gpumem-historial collect_rc=0: 4503/4506 tests collected (3 deselected)
2-gpumem-historial inventario_rc=0: [inventario] OK: los dos inventarios describen el repo y la maquina.
3-dmem-monitor collect_rc=0: 4492/4495 tests collected (3 deselected)
3-dmem-monitor inventario_rc=0: [inventario] OK: los dos inventarios describen el repo y la maquina.
4-cosecha-foro collect_rc=0: 4447/4450 tests collected (3 deselected)
4-cosecha-foro inventario_rc=0: [inventario] OK: los dos inventarios describen el repo y la maquina.
5-json-schema-subset collect_rc=0: 4406/4409 tests collected (3 deselected)
5-json-schema-subset inventario_rc=0: [inventario] OK: los dos inventarios describen el repo y la maquina.
6-aceptaciones-rescatadas collect_rc=0: 4406/4409 tests collected (3 deselected)
6-aceptaciones-rescatadas inventario_rc=0: [inventario] OK: los dos inventarios describen el repo y la maquina.
revert 6-aceptaciones-rescatadas rc=0
revert 5-json-schema-subset rc=0
revert 4-cosecha-foro rc=0
revert 3-dmem-monitor rc=0
revert 2-gpumem-historial rc=0
revert 1-unidades-muertas rc=0
OK: tree after reverts equals 80c7c3fb: 57c541a33b84c3f23f51b9eacdb77ddd334f2f02
rc=0

$ git diff --check 80c7c3fb...HEAD
rc=0

```

## Rojo: lectura fallida provocada

`<fault>` es un `git` en scratch que falla sólo al leer `80c7c3fb:bin/bb` y delega todo lo demás en `/usr/bin/git`.

```text
$ PATH="<fault>:$PATH" bash genera_lista.sh >/dev/null
fatal: injected read failure
genera_lista: cannot read bin/bb
rc=1
$ PATH="<fault>:$PATH" python3 consumidores.py >/dev/null
consumidores: cannot read bin/bb: Command '('git', '-C', '~/orca/workspaces/blackbox/poda-python/tasks/evidence/FEATURE-PODA-PYTHON-INVENTARIO-01', 'cat-file', 'blob', '80c7c3fb:bin/bb')' returned non-zero exit status 128.
rc=1
```

## Lo que el host no dejó leer (salida de `consumidores.py`)

```text
NO COMPROBADO: HOST:/etc/systemd/system/bb-dmem-guardia.service (sin permiso de lectura) ExecStart={ path=/bin/bash ; argv[]=/bin/bash ~/projects/blackbox/tools/dmem_modulo.sh guardia
NO COMPROBADO: HOST:/etc/systemd/system/basic.target.wants/bb-dmem-guardia.service (sin permiso de lectura) ExecStart={ path=/bin/bash ; argv[]=/bin/bash ~/projects/blackbox/tools/dmem_modulo.sh guardia
NO COMPROBADO: HOST:/etc/systemd/system/multi-user.target.wants/apport.service (enlace roto)
```

## Nota

- Los parches de `lotes/` se generaron en un repositorio desechable de scratch con `core.hooksPath=/dev/null` en sus commits.
  Los commits de este repositorio pasaron los hooks.
