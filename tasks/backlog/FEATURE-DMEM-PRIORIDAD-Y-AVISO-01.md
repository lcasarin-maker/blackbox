---
id: FEATURE-DMEM-PRIORIDAD-Y-AVISO-01
kind: task
domain: GPU
title: "Repartir la memoria GPU por prioridad y avisar al motor antes de rechazarlo"
status: open
etapa: "4"
severity: P3
origin: measured
satd_family: UNCLASSIFIED_DEBT
created: 2026-12-25
efecto: codigo
close_check: {"cmd": "python3 -m pytest -q -p no:cacheprovider tests/test_dmem_tope.py::test_prioridad_reserva_escritorio tests/test_dmem_tope.py::test_no_baja_bajo_uso tests/test_dmem_tope.py::test_restaura_propios tests/test_dmem_tope.py::test_avisa_antes_de_rechazar tests/test_dmem_consumidor.py::test_aplica_avisa_al_motor_y_restaura_al_salir tests/test_dmem_consumidor.py::test_un_solo_escritor_con_scripts_root", "expect": "exit_zero", "porque": "Falla hoy (rc 4): no existen esas pruebas. Cierra con el reparto y su consumidor probados sobre un cgroup simulado; activarlo es otro permiso."}
---

Depende de `DEBT-DMEM-KERNEL-EN-USO-01`: sin región `dmem` no hay nada que escribir.

## Antecedente

`FEATURE-DMEM-BOOSTERS-ADAPTAR-A-GB10-01` se cerró como `void_wontfix` el 2026-11-26 porque se retiró el módulo.
Su cosecha (`tasks/evidence/FEATURE-DMEM-BOOSTERS-ADAPTAR-A-GB10-01/cosecha.txt`) sigue vigente y se reutiliza.

## Por qué no se copia el booster tal cual

Los boosters escriben `dmem.low`, que protege a una aplicación cuando el driver desaloja a otra hacia la RAM.
En GB10 la memoria GPU ya es la RAM: desalojar ahí no libera nada. `low` por sí solo no aparta memoria.

## Qué se adopta

1. **Prioridad con `dmem.max`:** ajustar el techo de los lotes para que escritorio, SSH y el motor conserven margen.
2. **Escritura segura:** `O_NONBLOCK`, plazo por escritura, no bajar el techo por debajo del uso actual, no pisar
   valores ajenos, limpiar los propios huérfanos y restaurar al salir.
3. **Aviso antes del rechazo:** el parche ya emite `MEMACCT_SOFT_LIMIT_EXCEEDED` al cruzar `dmem.low`. Usarlo para
   pedir al motor que suelte caché o duerma. Es la versión útil en GB10 del `reclaim` de dmem propuesto en Linux.

`gnome-vram-booster` es GPL-3.0-or-later: tomar la idea, no el código. `dmemcg-booster` y
`Vram-Management-fix` son MIT.

## Candidato rechazado el 2026-12-27

Una revisión independiente rechazó `5d1dfc9e` (`apply_priority`, `restore_priority` y `warn_on_crossing` en `tools/dmem_tope.py`): nadie llama a esas funciones y sus guardas fallan. El código queda fuera de `master` y se conserva en el expediente de la limpieza. El siguiente candidato debe incluir su consumidor y cumplir esto:

- **Un solo escritor.** `adopted/root-scripts/dmem-tope-aplicar.sh` y `dmem-tope-quitar.sh` escriben `dmem.max` con otro registro. Un valor ajeno puesto durante el guardado se sobrescribe y la función devuelve éxito.
- **Uso al escribir.** El uso puede crecer entre la muestra y la escritura; el límite queda entonces por debajo del uso.
- **Identidad del cgroup.** Un cgroup renombrado se toma por ausente y se borra el único registro de su límite original.
- **Rutas.** La ruta validada se vuelve a abrir por nombre y el candado sigue enlaces.
- **Registro.** Validar el límite anterior antes de restaurarlo y sincronizar el directorio tras el reemplazo.
- **Reintento.** Una interrupción entre guardar el registro y poner el marcador deja el estado propio como ajeno.
- **Pruebas.** Fijar el tamaño de página, usar dos cgroups para el candado del registro e inyectar el reloj.

El parche descarta el evento de límite blando: el aviso debe calcularse leyendo `dmem.current` y `dmem.max`, y un salto entre lecturas puede rechazarse sin aviso.
