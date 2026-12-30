---
id: DEBT-FILA-RELOJ-ACOTADA-01
kind: task
domain: GPU
title: "La fila clock-gpu-ab-required sólo exige la evidencia A/B cuando el cambio toca el tope de reloj"
status: closed
etapa: "4"
severity: P2
origin: decision
satd_family: UNCLASSIFIED_DEBT
created: 2026-12-11
diferida_hasta: "al terminar la última ronda del plan de rondas"
close_check: {"cmd": "python3 -m pytest -q -p no:cacheprovider tests/test_fila_reloj_acotada.py", "expect": "exit_zero", "porque": "Hoy no existe la prueba. Cierra cuando demuestra que un cambio a enable-privileged.sh fuera de la sección del reloj no selecciona la exigencia A/B y que un cambio dentro de esa sección sí la exige."}
---

## Decisión de Luis, 2026-12-11

Acotar la fila `clock-gpu-ab-required` de `temis.json`. Hoy se dispara con cualquier cambio a
`enable-privileged.sh` y exige la evidencia de la prueba física A/B del tope de reloj, que no existe
(`tools.verify_clock_cap_tradeoff.verify()` da `status: unknown`, `could_not_run: 1`). Con eso bloqueó
el push de la pantalla negra (`DEBT-PANTALLA-NEGRA-ARRANQUE-01`) y bloquea el renombre
`CHORE-RENOMBRAR-LLM-LOCAL-01`, que sólo cambia dos textos de ayuda en ese archivo.

Descartados:
- dejar esos dos textos con el nombre viejo, porque la ayuda imprimiría un `docker inspect` que falla tras el despliegue;
- `git push --no-verify`, para no sentar precedente;
- hacer ahora la prueba A/B, porque ocupa la GPU durante horas y choca con la prueba del kernel 1027.

Riesgo aceptado: una vía que no reconozca un cambio al tope de reloj dentro de `enable-privileged.sh`
lo dejaría pasar sin evidencia. Por eso el acotamiento no puede ser sólo quitar la ruta.

## Diferida (Luis, 2026-12-11)

Es trabajo adicional al plan de rondas y se retoma al terminar la última ronda del plan de rondas. Mientras tanto, la parte de blackbox del renombre a llmlocal (aprobada, toca `enable-privileged.sh`) puede integrarse en local, pero no publicarse.

## Trabajo

1. Conservar la exigencia para la sección del reloj de `enable-privileged.sh`: el retiro de
   `atom-clock-lock` y la sección «4b. clock de la GPU». Para un cambio fuera de esa sección, la fila
   no exige la evidencia. Vías posibles, a elección del ejecutor y con justificación:
   - que el comando de la fila revise el diff de `enable-privileged.sh` contra la base y decida;
   - o mover la sección del reloj a un script propio y fijar la fila a ese script.
   Si elige mover la sección, el commit toca `enable-privileged.sh` y esa vez sí exigirá la
   evidencia, así que debe explicar cómo se publica.
2. Prueba `tests/test_fila_reloj_acotada.py`, roja→verde con control negativo:
   - un diff que cambia sólo un texto ajeno al reloj no exige la evidencia;
   - un diff que cambia `-lgc`, `atom-clock-lock` o la sección 4b sí la exige;
   - las demás rutas de `applies_to` siguen exigiéndola.
3. Entrada en `DECISIONS.md` con la decisión y lo descartado. Actualizar la entrada del 2026-12-0x
   sobre `applies_to` de `clock-gpu-ab-required` sin borrar su historia.

## Límites

- No tocar el tope de reloj, la unidad `atom-clock-lock` ni los verificadores.
- No cambiar otras filas de `temis.json`.
- No correr la prueba física A/B.

## Cierre (2026-12-30)

- `temis.json`: la fila `clock-gpu-ab-required` conserva `enable-privileged.sh` en `applies_to` e inspecciona `git diff -U0 $TEMIS_BASE HEAD -- enable-privileged.sh` cuando es el único archivo de la política modificado; sólo exige evidencia A/B si el diff toca `atom-clock-lock`, `-lgc` o la sección `4b` (`# --- 4b.` .. `# --- 5.`).
- `DECISIONS.md`: actualizada la entrada del 2026-12-01 y agregada la entrada del 2026-12-11 / 2026-12-30 con la decisión y lo descartado.
- `tests/test_fila_reloj_acotada.py`: 7 pruebas (controles positivo y negativos para texto ajeno, `atom-clock-lock`, `-lgc`, sección `4b`, otras rutas de `applies_to` y archivo ajeno).

Evidencia literal:
```text
$ python3 -m pytest -q -p no:cacheprovider tests/test_fila_reloj_acotada.py && python3 -m tools.inventario --root . --check
.......                                                                  [100%]
7 passed in 0.97s
[inventario] HALLAZGOS: 0
[inventario] OK: los dos inventarios describen el repo y la maquina.
```
